//! The `tsl` command line tool.

mod config;
mod doc;
mod tsconfig;

use std::{io::Write, process::ExitCode};

use ts_lite::{generate_rust_bindings, CompiledModule, Error, Type, Vm};

const USAGE: &str = "\
usage: tsl run [--config <tslite.json>] [--no-jit] [--no-std] [--ext <module>]... [--ext-dir <dir>]... [--tsconfig <tsconfig.json>] [--jit-report] [--time] [--gc-stw] [--gc-verify] [--heap-dump] [file.ts|file.tslc] [args...]
       tsl build [--config <tslite.json>] [--no-jit] [--no-std] [--ext <module>]... [--ext-dir <dir>]... [-o <out.tslc>] [file.ts]
       tsl build --target js [--jsx <module>] [--tsconfig <tsconfig.json>] [-o <dir>] [file.ts]
       tsl check [--config <tslite.json>] [--no-std] [--ext <module>]... [--ext-dir <dir>]... [--decl <host.d.ts>]... [--tsconfig <tsconfig.json>] [--perf-report] [--perf-verbose] [file.ts]
       tsl bindgen [--config <tslite.json>] [--no-std] [--ext <module>]... [--ext-dir <dir>]... [--name <StructName>] [-o <out.rs>] [file.ts]
       tsl dts [--config <tslite.json>] [--no-std] [--ext <module>]... [--ext-dir <dir>]...
       tsl doc [--no-std] [--no-prelude] [--exclude <pattern>]... [--title <title>] [--theme <theme>] [--custom-css <file>] [-o <dir>] [file.ts|dir]...

Options go before the file (`--` ends them); the arguments after the file
are the script's (`process.argv`).";

/// Stack size of the thread that runs programs: natively compiled code
/// recurses on the machine stack (reserved address space; memory is only
/// committed when used).
const STACK_SIZE: usize = 256 << 20;

fn main() -> ExitCode {
    std::thread::Builder::new()
        .name("tsl".into())
        .stack_size(STACK_SIZE)
        .spawn(real_main)
        .expect("start the main thread")
        .join()
        .unwrap_or(ExitCode::FAILURE)
}

/// The parsed command line: options up to the file, then the file and the
/// script's own arguments (never read as options).
#[derive(Default)]
struct Cli {
    cmd: String,
    config: Option<String>,
    no_jit: bool,
    no_std: bool,
    jit_report: bool,
    time: bool,
    gc_stw: bool,
    gc_verify: bool,
    heap_dump: bool,
    perf: Perf,
    decls: Vec<String>,
    tsconfig: Option<String>,
    exts: Vec<String>,
    ext_dirs: Vec<String>,
    name: Option<String>,
    out: Option<String>,
    target: Option<String>,
    jsx: Option<String>,
    file: Option<String>,
    script_args: Vec<String>,
}

impl Cli {
    /// Parses `args` (without the program name) in one pass: the first
    /// positional argument is the command, the second the file; everything
    /// after the file belongs to the script. `--` ends the options.
    fn parse(args: impl IntoIterator<Item = String>) -> Result<Cli, String> {
        let mut cli = Cli::default();
        let mut args = args.into_iter();
        let mut options = true;
        while let Some(arg) = args.next() {
            if cli.file.is_some() {
                cli.script_args.push(arg);
                continue;
            }
            if options && arg.starts_with('-') && arg != "-" {
                let mut value = |name: &str| {
                    args.next()
                        .ok_or_else(|| format!("option `{name}` needs a value"))
                };
                match arg.as_str() {
                    "--" => options = false,
                    "--config" => cli.config = Some(value(&arg)?),
                    "--no-jit" => cli.no_jit = true,
                    "--no-std" => cli.no_std = true,
                    "--jit-report" => cli.jit_report = true,
                    "--time" => cli.time = true,
                    "--gc-stw" => cli.gc_stw = true,
                    "--gc-verify" => cli.gc_verify = true,
                    "--heap-dump" => cli.heap_dump = true,
                    "--perf-report" => cli.perf.report = true,
                    "--perf-verbose" => cli.perf.verbose = true,
                    "--decl" => cli.decls.push(value(&arg)?),
                    "--tsconfig" => cli.tsconfig = Some(value(&arg)?),
                    "--ext" => cli.exts.push(value(&arg)?),
                    "--ext-dir" => cli.ext_dirs.push(value(&arg)?),
                    "--name" => cli.name = Some(value(&arg)?),
                    "--target" => cli.target = Some(value(&arg)?),
                    "--jsx" => cli.jsx = Some(value(&arg)?),
                    "-o" | "--out" => cli.out = Some(value(&arg)?),
                    _ => return Err(format!("unknown option `{arg}`")),
                }
            } else if cli.cmd.is_empty() {
                cli.cmd = arg;
            } else {
                cli.file = Some(arg);
            }
        }
        Ok(cli)
    }
}

/// The settings of a command: the command line over the project file.
struct Settings {
    jit: bool,
    enable_std: bool,
    gc: ts_lite::GcConfig,
    decls: Vec<String>,
    exts: Vec<String>,
    ext_dirs: Vec<String>,
}

impl Settings {
    fn new(cli: &Cli, project: Option<&(std::path::PathBuf, config::ProjectConfig)>) -> Settings {
        let cfg = project.map(|(_, c)| c);
        let flag = |cli: bool, cfg_flag: fn(&config::ProjectConfig) -> Option<bool>| {
            cli || cfg.and_then(cfg_flag).unwrap_or(false)
        };
        let mut s = Settings {
            jit: !flag(cli.no_jit, |c| c.no_jit),
            enable_std: !flag(cli.no_std, |c| c.no_std),
            gc: ts_lite::GcConfig {
                // Stop-the-world collections instead of incremental
                // marking (for comparisons).
                incremental: !flag(cli.gc_stw, |c| c.gc_stw),
                verify: flag(cli.gc_verify, |c| c.gc_verify),
                ..Default::default()
            },
            decls: Vec::new(),
            exts: Vec::new(),
            ext_dirs: Vec::new(),
        };
        if let Some((file, cfg)) = project {
            let rel = |xs: &[String]| -> Vec<String> {
                xs.iter().map(|x| config::resolve_rel(file, x)).collect()
            };
            s.decls = rel(&cfg.decls);
            s.exts = rel(&cfg.exts);
            s.ext_dirs = rel(&cfg.ext_dirs);
        }
        s.decls.extend(cli.decls.iter().cloned());
        s.exts.extend(cli.exts.iter().cloned());
        s.ext_dirs.extend(cli.ext_dirs.iter().cloned());
        s
    }

    fn vm(&self, jit: bool, argv: Vec<String>) -> ts_lite::Result<Vm> {
        new_vm(
            jit,
            self.enable_std,
            self.gc,
            &self.exts,
            &self.ext_dirs,
            argv,
        )
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn real_main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("doc") {
        return doc::run_doc(&args[1..]);
    }
    if matches!(
        args.first().map(String::as_str),
        Some("-h" | "--help" | "help")
    ) {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let cli = match Cli::parse(args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return usage();
        }
    };
    let project = match config::load_config(cli.config.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let settings = Settings::new(&cli, project.as_ref());
    if cli.cmd == "dts" {
        if cli.file.is_some() {
            return usage();
        }
        return match settings.vm(false, Vec::new()) {
            Ok(vm) => {
                print!("{}", vm.host_declarations());
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        };
    }
    if !matches!(cli.cmd.as_str(), "run" | "build" | "check" | "bindgen") {
        return usage();
    }
    let entry = project
        .as_ref()
        .and_then(|(f, c)| c.entry.as_deref().map(|e| config::resolve_rel(f, e)));
    let Some(path) = cli.file.clone().or(entry) else {
        return usage();
    };
    if cli.cmd != "run" && !cli.script_args.is_empty() {
        return usage();
    }
    let path = path.as_str();
    if cli.cmd == "run" {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("error: cannot read `{path}`: {e}");
                return ExitCode::from(2);
            }
        };
        return run(path, &bytes, &settings, &cli);
    }
    let source = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read `{path}`: {e}");
            return ExitCode::from(2);
        }
    };
    match (cli.cmd.as_str(), cli.target.as_deref()) {
        ("build", Some("js")) => build_js(path, &source, &settings, &cli),
        (_, Some(target)) => {
            eprintln!("error: unknown target `{target}` (`tsl build --target js`)");
            usage()
        }
        ("build", _) => {
            let dest = cli.out.clone().unwrap_or_else(|| {
                std::path::Path::new(path)
                    .with_extension("tslc")
                    .to_string_lossy()
                    .into_owned()
            });
            build(path, &source, &dest, &settings)
        }
        ("bindgen", _) => {
            let struct_name = cli
                .name
                .clone()
                .unwrap_or_else(|| default_struct_name(path));
            bindgen_cmd(path, &source, &struct_name, cli.out.as_deref(), &settings)
        }
        _ => check(path, &source, &settings, cli.tsconfig.as_deref(), cli.perf),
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

fn register_std_extensions(vm: &mut Vm) -> ts_lite::Result<()> {
    let _ = vm;
    #[cfg(feature = "std-path")]
    vm.register_extension(tsl_std_path::entry)?;
    #[cfg(feature = "std-os")]
    vm.register_extension(tsl_std_os::entry)?;
    #[cfg(feature = "std-fs")]
    vm.register_extension(tsl_std_fs::entry)?;
    #[cfg(feature = "std-process")]
    vm.register_extension(tsl_std_process::entry)?;
    #[cfg(feature = "std-crypto")]
    vm.register_extension(tsl_std_crypto::entry)?;
    #[cfg(feature = "std-zlib")]
    vm.register_extension(tsl_std_zlib::entry)?;
    #[cfg(feature = "std-net")]
    vm.register_extension(tsl_std_net::entry)?;
    Ok(())
}

fn new_vm(
    jit: bool,
    enable_std: bool,
    gc: ts_lite::GcConfig,
    exts: &[String],
    ext_dirs: &[String],
    argv: Vec<String>,
) -> ts_lite::Result<Vm> {
    let mut vm = Vm::with_config(ts_lite::VmConfig {
        jit,
        gc,
        ..ts_lite::VmConfig::default()
    });
    vm.set_args(argv);
    vm.register_fn("print", &[Type::Str], Type::Void, |cx, args| {
        // A closed pipe is ignored (`println!` would panic).
        let _ = writeln!(std::io::stdout().lock(), "{}", cx.str(args[0]));
        Ok(0)
    })?;
    if enable_std {
        register_std_extensions(&mut vm)?;
    }
    for ext in exts {
        vm.load_native(ext)?;
    }
    for dir in ext_dirs {
        vm.load_native_dir(dir)?;
    }
    Ok(vm)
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

fn bindgen_cmd(
    path: &str,
    source: &str,
    struct_name: &str,
    out_path: Option<&str>,
    settings: &Settings,
) -> ExitCode {
    let mut vm = match settings.vm(false, Vec::new()) {
        Ok(vm) => vm,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let compiled = match vm.compile(path, source) {
        Ok(c) => c,
        Err(Error::Compile { rendered, .. }) => {
            eprint!("{rendered}");
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let code = generate_rust_bindings(struct_name, &compiled);
    match out_path {
        Some(dest) => match std::fs::write(dest, code) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: cannot write `{dest}`: {e}");
                ExitCode::FAILURE
            }
        },
        None => {
            print!("{code}");
            ExitCode::SUCCESS
        }
    }
}

fn build(path: &str, source: &str, dest: &str, settings: &Settings) -> ExitCode {
    // With the JIT, the module keeps its MIR (for native code at load).
    let include_mir = settings.jit;
    let mut vm = match settings.vm(include_mir, vec!["tsl".to_string(), path.to_string()]) {
        Ok(vm) => vm,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut compiled = match vm.compile(path, source) {
        Ok(c) => c,
        Err(Error::Compile { rendered, .. }) => {
            eprint!("{rendered}");
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    if !include_mir {
        compiled.strip_mir();
    }
    let bytes = match compiled.to_bytes() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = std::fs::write(dest, &bytes) {
        eprintln!("error: cannot write `{dest}`: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// `tsl build --target js`: the program's modules as JavaScript files, in
/// the directory `-o` names (`js` next to the file).
fn build_js(path: &str, source: &str, settings: &Settings, cli: &Cli) -> ExitCode {
    let out = match &cli.out {
        Some(dir) => std::path::PathBuf::from(dir),
        None => std::path::Path::new(path).with_file_name("js"),
    };
    let options = ts_lite::JsOptions {
        jsx: match &cli.jsx {
            Some(module) => ts_lite::Jsx::Automatic(module.clone()),
            None => ts_lite::Jsx::Preserve,
        },
        runtime: "ts-lite-runtime.js".into(),
        files: true,
        ..ts_lite::JsOptions::default()
    };
    let built = settings.vm(false, Vec::new()).and_then(|mut vm| {
        if let Some(config) = &cli.tsconfig {
            let project = tsconfig::load(config).map_err(Error::State)?;
            vm.set_project(project);
        }
        vm.compile_js(path, source, &options)
    });
    match built {
        Ok(program) => match program.write(&out) {
            Ok(main) => {
                println!("{}", main.display());
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: cannot write to `{}`: {e}", out.display());
                ExitCode::FAILURE
            }
        },
        Err(Error::Compile { rendered, .. }) => {
            eprint!("{rendered}");
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(path: &str, input: &[u8], settings: &Settings, cli: &Cli) -> ExitCode {
    let exec = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "tsl".to_string());
    let mut argv = vec![exec, path.to_string()];
    argv.extend(cli.script_args.iter().cloned());
    let mut vm = match settings.vm(settings.jit, argv) {
        Ok(vm) => vm,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Some(t) = &cli.tsconfig {
        match tsconfig::load(t) {
            Ok(project) => vm.set_project(project),
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        }
    }
    // The module (source or precompiled .tslc), then the event loop.
    let mut idle = std::time::Duration::ZERO;
    let load_res = if CompiledModule::is_tslc(input) {
        vm.load_bytes(input)
    } else {
        match std::str::from_utf8(input) {
            Ok(source) => vm.load(path, source),
            Err(e) => {
                eprintln!("error: `{path}` is not valid UTF-8 or a .tslc binary: {e}");
                return ExitCode::from(2);
            }
        }
    };
    let result = load_res.and_then(|()| {
        let start = std::time::Instant::now();
        let r = vm.block_on_idle();
        idle = start.elapsed();
        r
    });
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
    match result {
        Ok(()) => finished_code(),
        Err(Error::Compile { rendered, .. }) => {
            eprint!("{rendered}");
            ExitCode::FAILURE
        }
        Err(Error::Runtime(ts_lite::RuntimeError {
            kind: ts_lite::ErrorKind::Exit(code),
            ..
        })) => ExitCode::from(code as u8),
        Err(e) => {
            eprintln!("uncaught {e}");
            ExitCode::FAILURE
        }
    }
}

/// Performance warning options of `tsl check` (design doc 1.2.4).
#[derive(Default, Clone, Copy)]
struct Perf {
    /// Print a summary per function.
    report: bool,
    /// Also show P1 notes.
    verbose: bool,
}

/// Checks a script against the host functions of `tsl run` and those in
/// the declaration files.
fn check(
    path: &str,
    source: &str,
    settings: &Settings,
    tsconfig: Option<&str>,
    perf: Perf,
) -> ExitCode {
    let decls = &settings.decls;
    let mut vm = match settings.vm(false, vec!["tsl".to_string(), path.to_string()]) {
        Ok(vm) => vm,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Some(t) = tsconfig {
        match tsconfig::load(t) {
            Ok(project) => vm.set_project(project),
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        }
    }
    let mut texts = Vec::new();
    for d in decls {
        match std::fs::read_to_string(d) {
            Ok(t) => texts.push((d.as_str(), t)),
            Err(e) => {
                eprintln!("error: cannot read `{d}`: {e}");
                return ExitCode::from(2);
            }
        }
    }
    let declarations: Vec<(&str, &str)> = texts.iter().map(|(n, t)| (*n, t.as_str())).collect();
    let result = match vm.check(path, source, &declarations) {
        Ok(r) => r,
        Err(Error::Compile { rendered, .. }) => {
            eprint!("{rendered}");
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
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
    if diags.has_errors() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::Cli;

    fn parse(args: &[&str]) -> Result<Cli, String> {
        Cli::parse(args.iter().map(|a| a.to_string()))
    }

    #[test]
    fn options_after_the_file_belong_to_the_script() {
        let cli = parse(&["run", "--time", "tool.ts", "-o", "out.txt", "--time"]).unwrap();
        assert_eq!(cli.cmd, "run");
        assert!(cli.time);
        assert_eq!(cli.out, None);
        assert_eq!(cli.file.as_deref(), Some("tool.ts"));
        assert_eq!(cli.script_args, ["-o", "out.txt", "--time"]);
    }

    #[test]
    fn options_before_the_command_and_values() {
        let cli = parse(&[
            "--no-jit", "build", "--ext", "a.dll", "-o", "x.tslc", "m.ts",
        ])
        .unwrap();
        assert!(cli.no_jit);
        assert_eq!(cli.cmd, "build");
        assert_eq!(cli.exts, ["a.dll"]);
        assert_eq!(cli.out.as_deref(), Some("x.tslc"));
        assert_eq!(cli.file.as_deref(), Some("m.ts"));
    }

    #[test]
    fn unknown_options_and_missing_values_are_errors() {
        assert_eq!(
            parse(&["run", "--tme", "a.ts"]).err().unwrap(),
            "unknown option `--tme`"
        );
        assert!(parse(&["run", "--ext"]).is_err());
    }

    #[test]
    fn double_dash_ends_the_options() {
        let cli = parse(&["run", "--", "-weird.ts", "x"]).unwrap();
        assert_eq!(cli.file.as_deref(), Some("-weird.ts"));
        assert_eq!(cli.script_args, ["x"]);
    }
}
