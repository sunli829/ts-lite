//! The `tsl` command line tool.

mod args;
mod config;
mod doc;
mod tsconfig;

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};

use args::{Cli, Settings, USAGE};
use ts_lite::{generate_rust_bindings, CompiledModule, Error, Vm};

/// Stack size of the thread that runs programs: natively compiled code
/// recurses on the machine stack (reserved address space; memory is only
/// committed when used).
const STACK_SIZE: usize = 256 << 20;

fn main() -> ExitCode {
    std::thread::Builder::new()
        .name("tsl".into())
        .stack_size(STACK_SIZE)
        .spawn(|| match real_main() {
            Ok(code) => code,
            Err(failure) => failure.report(),
        })
        .expect("start the main thread")
        .join()
        .unwrap_or(ExitCode::FAILURE)
}

/// Why a command did not do its work.
enum Failure {
    /// A wrong command line: what is wrong, if there is more to say than
    /// how the command is used (exit code 2).
    Usage(Option<String>, &'static str),
    /// An input that cannot be used, such as a file that cannot be read
    /// (exit code 2).
    Setup(String),
    /// Errors in the program, as text (exit code 1).
    Program(String),
    /// Anything else (exit code 1).
    Other(String),
}

impl Failure {
    /// Prints it and gives the exit code.
    fn report(self) -> ExitCode {
        match self {
            Failure::Usage(message, usage) => {
                if let Some(message) = message {
                    eprintln!("error: {message}");
                }
                eprintln!("{usage}");
                ExitCode::from(2)
            }
            Failure::Setup(message) => {
                eprintln!("error: {message}");
                ExitCode::from(2)
            }
            Failure::Program(rendered) => {
                eprint!("{rendered}");
                ExitCode::FAILURE
            }
            Failure::Other(message) => {
                eprintln!("error: {message}");
                ExitCode::FAILURE
            }
        }
    }
}

impl From<Error> for Failure {
    fn from(e: Error) -> Failure {
        match e {
            Error::Compile { rendered, .. } => Failure::Program(rendered),
            e => Failure::Other(e.to_string()),
        }
    }
}

type CommandResult = Result<ExitCode, Failure>;

/// `r`, whose error is that of doing `what` (`read`, `write`) to `path`.
fn file<T>(what: &str, path: impl AsRef<Path>, r: std::io::Result<T>) -> Result<T, String> {
    r.map_err(|e| format!("cannot {what} `{}`: {e}", path.as_ref().display()))
}

/// The text of the input file `path`.
fn read_text(path: impl AsRef<Path>) -> Result<String, Failure> {
    file("read", &path, std::fs::read_to_string(&path)).map_err(Failure::Setup)
}

fn real_main() -> CommandResult {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("doc") => return doc::run_doc(&args[1..]),
        Some("-h" | "--help" | "help") => {
            println!("{USAGE}");
            return Ok(ExitCode::SUCCESS);
        }
        _ => {}
    }
    let usage = || Failure::Usage(None, USAGE);
    let cli = Cli::parse(args).map_err(|e| Failure::Usage(Some(e), USAGE))?;
    let settings = Settings::load(&cli)?;
    match cli.cmd.as_str() {
        "dts" if cli.file.is_none() => {
            print!("{}", settings.vm(false, Vec::new())?.host_declarations());
            return Ok(ExitCode::SUCCESS);
        }
        "run" => {}
        "build" | "check" | "bindgen" if cli.script_args.is_empty() => {}
        _ => return Err(usage()),
    }
    let path = cli.file.as_ref().or(settings.entry.as_ref());
    let path = path.ok_or_else(usage)?.as_str();
    match (cli.cmd.as_str(), cli.target.as_deref()) {
        ("run", _) => run(path, &settings, &cli),
        ("build", Some("js")) => build_js(path, &settings, &cli),
        (_, Some(target)) => Err(Failure::Usage(
            Some(format!(
                "unknown target `{target}` (`tsl build --target js`)"
            )),
            USAGE,
        )),
        ("build", None) => build(path, &settings, &cli),
        ("bindgen", None) => bindgen(path, &settings, &cli),
        _ => check(path, &settings, cli.perf),
    }
}

/// The exit status of a program that finished normally: its
/// `process.exitCode`.
fn finished_code() -> ExitCode {
    #[cfg(feature = "std-process")]
    {
        ExitCode::from(tsl_std_process::exit_code() as u8)
    }
    #[cfg(not(feature = "std-process"))]
    ExitCode::SUCCESS
}

fn default_struct_name(path: &str) -> String {
    let stem = std::path::Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Module");
    let mut out = String::new();
    let mut upper = true;
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() {
            if upper {
                out.push(ch.to_ascii_uppercase());
                upper = false;
            } else {
                out.push(ch);
            }
        } else {
            upper = true;
        }
    }
    if out.is_empty() || out.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        format!("Mod{out}")
    } else {
        out
    }
}

/// `tsl bindgen`: a Rust struct with the exported functions of a program.
fn bindgen(path: &str, settings: &Settings, cli: &Cli) -> CommandResult {
    let source = read_text(path)?;
    let compiled = settings.vm(false, Vec::new())?.compile(path, &source)?;
    let name = cli.name.clone();
    let name = name.unwrap_or_else(|| default_struct_name(path));
    let code = generate_rust_bindings(&name, &compiled);
    match &cli.out {
        Some(out) => file("write", out, std::fs::write(out, code)).map_err(Failure::Other)?,
        None => print!("{code}"),
    }
    Ok(ExitCode::SUCCESS)
}

/// `tsl build`: the program as bytecode.
fn build(path: &str, settings: &Settings, cli: &Cli) -> CommandResult {
    let source = read_text(path)?;
    // With the JIT, the module keeps its MIR (for native code at load).
    let mut vm = settings.vm(settings.jit, vec!["tsl".to_string(), path.to_string()])?;
    let mut compiled = vm.compile(path, &source)?;
    if !settings.jit {
        compiled.strip_mir();
    }
    let out = match &cli.out {
        Some(out) => PathBuf::from(out),
        None => Path::new(path).with_extension("tslc"),
    };
    file("write", &out, std::fs::write(&out, compiled.to_bytes()?)).map_err(Failure::Other)?;
    Ok(ExitCode::SUCCESS)
}

/// `tsl build --target js`: the program's modules as JavaScript files, in
/// the directory `-o` names (`js` next to the file).
fn build_js(path: &str, settings: &Settings, cli: &Cli) -> CommandResult {
    let source = read_text(path)?;
    let options = ts_lite::JsOptions {
        jsx: match &cli.jsx {
            Some(module) => ts_lite::Jsx::Automatic(module.clone()),
            None => ts_lite::Jsx::Preserve,
        },
        runtime: "ts-lite-runtime.js".into(),
        files: true,
        ..ts_lite::JsOptions::default()
    };
    let mut vm = settings.vm(false, Vec::new())?;
    let program = vm.compile_js(path, &source, &options)?;
    let out = match &cli.out {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(path).with_file_name("js"),
    };
    let main = file("write to", &out, program.write(&out)).map_err(Failure::Other)?;
    println!("{}", main.display());
    Ok(ExitCode::SUCCESS)
}

/// `tsl run`: runs a program, as source or compiled (`.tslc`).
fn run(path: &str, settings: &Settings, cli: &Cli) -> CommandResult {
    let input = file("read", path, std::fs::read(path)).map_err(Failure::Setup)?;
    let exec = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "tsl".to_string());
    let mut argv = vec![exec, path.to_string()];
    argv.extend(cli.script_args.iter().cloned());
    let mut vm = settings.vm(settings.jit, argv)?;
    // The module (source or precompiled .tslc), then the event loop.
    let mut idle = std::time::Duration::ZERO;
    let load_res = if CompiledModule::is_tslc(&input) {
        vm.load_bytes(&input)
    } else {
        let source = std::str::from_utf8(&input).map_err(|e| {
            Failure::Setup(format!(
                "`{path}` is not valid UTF-8 or a .tslc binary: {e}"
            ))
        })?;
        vm.load(path, source)
    };
    let result = load_res.and_then(|()| {
        let start = std::time::Instant::now();
        let r = vm.block_on_idle();
        idle = start.elapsed();
        r
    });
    report(&vm, idle, cli);
    match result {
        Ok(()) => Ok(finished_code()),
        Err(Error::Runtime(ts_lite::RuntimeError {
            kind: ts_lite::ErrorKind::Exit(code),
            ..
        })) => Ok(ExitCode::from(code as u8)),
        Err(e @ Error::Compile { .. }) => Err(e.into()),
        Err(e) => {
            eprintln!("uncaught {e}");
            Ok(ExitCode::FAILURE)
        }
    }
}

/// Prints what `--time`, `--jit-report` and `--heap-dump` ask for, after a
/// run (`idle`: the time in the event loop).
fn report(vm: &Vm, idle: std::time::Duration, cli: &Cli) {
    if cli.time {
        let t = vm.load_timings();
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
        eprintln!(
            "compile {:.2} ms, jit {:.2} ms ({} functions), run {:.2} ms",
            ms(t.compile),
            ms(t.jit),
            vm.native_functions(),
            ms(t.init + idle)
        );
        let g = vm.gc_stats();
        eprintln!(
            "gc {} collections ({} incremental), {} pauses: max {:.0} µs, p99 <= {} µs, total {:.2} ms",
            g.collections,
            g.incremental_collections,
            g.pauses,
            g.pause_max_ns as f64 / 1000.0,
            g.pause_quantile_us(0.99),
            g.pause_total_ns as f64 / 1e6
        );
    }
    if cli.jit_report {
        let (native, interpreted) = vm.function_tiers();
        eprintln!("native ({}): {}", native.len(), native.join(", "));
        eprintln!(
            "interpreted ({}): {}",
            interpreted.len(),
            interpreted.join(", ")
        );
    }
    if cli.heap_dump {
        let dump = vm.heap_dump();
        let total_count: u64 = dump.iter().map(|e| e.count).sum();
        let total_bytes: usize = dump.iter().map(|e| e.bytes).sum();
        eprintln!("heap dump ({total_count} objects, {total_bytes} bytes):");
        for entry in dump {
            eprintln!(
                "  {:>8}  {:>10} B  {}",
                entry.count, entry.bytes, entry.name
            );
        }
    }
}

/// `tsl check`: checks a program against the host functions of `tsl run`
/// and those in the declaration files.
fn check(path: &str, settings: &Settings, perf: args::Perf) -> CommandResult {
    let source = read_text(path)?;
    let mut vm = settings.vm(false, vec!["tsl".to_string(), path.to_string()])?;
    let mut declarations = Vec::new();
    for d in &settings.decls {
        declarations.push((d.as_str(), read_text(d)?));
    }
    let declarations: Vec<(&str, &str)> =
        declarations.iter().map(|(n, t)| (*n, t.as_str())).collect();
    let result = vm.check(path, &source, &declarations)?;
    if perf.report {
        eprint!("{}", result.perf_report);
    }
    let mut diags = result.diagnostics;
    if !perf.verbose {
        diags.retain(|d| !(d.is_perf() && d.severity == ts_lite::Severity::Info));
    }
    if !diags.is_empty() {
        eprint!("{}", vm.render(&diags));
    }
    Ok(if diags.has_errors() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}
