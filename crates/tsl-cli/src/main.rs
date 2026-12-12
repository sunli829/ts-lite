//! The `tsl` command line tool.

mod config;
mod doc;

use std::process::ExitCode;

use ts_lite::{generate_rust_bindings, CompiledModule, Error, Type, Vm};

const USAGE: &str = "\
usage: tsl run [--config <tslite.json>] [--no-jit] [--no-std] [--ext <module>]... [--ext-dir <dir>]... [--jit-report] [--time] [--gc-stw] [--gc-verify] [--heap-dump] [file.ts|file.tslc] [args...]
       tsl build [--config <tslite.json>] [--no-jit] [--no-std] [--ext <module>]... [--ext-dir <dir>]... [-o <out.tslc>] [file.ts]
       tsl check [--config <tslite.json>] [--no-std] [--ext <module>]... [--ext-dir <dir>]... [--decl <host.d.ts>]... [--deny-dynamic] [--perf-report] [--perf-verbose] [file.ts]
       tsl bindgen [--config <tslite.json>] [--no-std] [--ext <module>]... [--ext-dir <dir>]... [--name <StructName>] [-o <out.rs>] [file.ts]
       tsl dts [--config <tslite.json>] [--no-std] [--ext <module>]... [--ext-dir <dir>]...
       tsl doc [--no-std] [--no-prelude] [--exclude <pattern>]... [--title <title>] [--theme <theme>] [--custom-css <file>] [-o <dir>] [file.ts|dir]...";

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

fn real_main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("doc") {
        return doc::run_doc(&args[1..]);
    }
    let mut config_path: Option<String> = None;
    while let Some(i) = args.iter().position(|a| a == "--config") {
        if i + 1 >= args.len() {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
        config_path = Some(args.remove(i + 1));
        args.remove(i);
    }
    let project_cfg = match config::load_config(config_path.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let before = args.len();
    args.retain(|a| a != "--no-jit");
    let cli_no_jit = args.len() != before;
    let jit = !(cli_no_jit
        || project_cfg
            .as_ref()
            .and_then(|(_, c)| c.no_jit)
            .unwrap_or(false));
    let before = args.len();
    args.retain(|a| a != "--no-std");
    let cli_no_std = args.len() != before;
    let enable_std = !(cli_no_std
        || project_cfg
            .as_ref()
            .and_then(|(_, c)| c.no_std)
            .unwrap_or(false));
    let before = args.len();
    args.retain(|a| a != "--jit-report");
    let report = args.len() != before;
    let before = args.len();
    args.retain(|a| a != "--time");
    let time = args.len() != before;
    let before = args.len();
    args.retain(|a| a != "--gc-stw");
    // Stop-the-world collections instead of incremental marking (for
    // comparisons).
    let stw = (args.len() != before)
        || project_cfg
            .as_ref()
            .and_then(|(_, c)| c.gc_stw)
            .unwrap_or(false);
    STW.store(stw, std::sync::atomic::Ordering::Relaxed);
    let before = args.len();
    args.retain(|a| a != "--gc-verify");
    let gc_verify = (args.len() != before)
        || project_cfg
            .as_ref()
            .and_then(|(_, c)| c.gc_verify)
            .unwrap_or(false);
    GC_VERIFY.store(gc_verify, std::sync::atomic::Ordering::Relaxed);
    let before = args.len();
    args.retain(|a| a != "--heap-dump");
    let heap_dump = args.len() != before;
    let mut perf = Perf::default();
    for (flag, on) in [
        ("--deny-dynamic", &mut perf.deny),
        ("--perf-report", &mut perf.report),
        ("--perf-verbose", &mut perf.verbose),
    ] {
        let before = args.len();
        args.retain(|a| a != flag);
        *on = args.len() != before;
    }
    if project_cfg
        .as_ref()
        .and_then(|(_, c)| c.deny_dynamic)
        .unwrap_or(false)
    {
        perf.deny = true;
    }
    let mut decls = Vec::new();
    let mut exts = Vec::new();
    let mut ext_dirs = Vec::new();
    if let Some((ref cfg_file, ref cfg)) = project_cfg {
        for d in &cfg.decls {
            decls.push(config::resolve_rel(cfg_file, d));
        }
        for e in &cfg.exts {
            exts.push(config::resolve_rel(cfg_file, e));
        }
        for d in &cfg.ext_dirs {
            ext_dirs.push(config::resolve_rel(cfg_file, d));
        }
    }
    while let Some(i) = args.iter().position(|a| a == "--decl") {
        if i + 1 >= args.len() {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
        decls.push(args.remove(i + 1));
        args.remove(i);
    }
    while let Some(i) = args.iter().position(|a| a == "--ext") {
        if i + 1 >= args.len() {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
        exts.push(args.remove(i + 1));
        args.remove(i);
    }
    while let Some(i) = args.iter().position(|a| a == "--ext-dir") {
        if i + 1 >= args.len() {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
        ext_dirs.push(args.remove(i + 1));
        args.remove(i);
    }
    let mut bindgen_name: Option<String> = None;
    while let Some(i) = args.iter().position(|a| a == "--name") {
        if i + 1 >= args.len() {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
        bindgen_name = Some(args.remove(i + 1));
        args.remove(i);
    }
    let mut out_path: Option<String> = None;
    while let Some(i) = args.iter().position(|a| a == "-o" || a == "--out") {
        if i + 1 >= args.len() {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
        out_path = Some(args.remove(i + 1));
        args.remove(i);
    }
    if args == ["dts"] {
        match new_vm(false, enable_std, &exts, &ext_dirs, Vec::new()) {
            Ok(vm) => {
                print!("{}", vm.host_declarations());
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
    if args.is_empty() {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let cmd = args[0].as_str();
    let entry_from_cfg = project_cfg
        .as_ref()
        .and_then(|(f, c)| c.entry.as_deref().map(|e| config::resolve_rel(f, e)));
    let (path, script_args) = if args.len() >= 2 {
        (args[1].clone(), args[2..].to_vec())
    } else if let Some(entry) = entry_from_cfg {
        (entry, Vec::new())
    } else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let path = path.as_str();
    if (cmd == "check" || cmd == "build" || cmd == "bindgen") && !script_args.is_empty() {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    match cmd {
        "run" => {
            let bytes = match std::fs::read(path) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("error: cannot read `{path}`: {e}");
                    return ExitCode::from(2);
                }
            };
            run(
                path,
                &bytes,
                RunOpts {
                    jit,
                    enable_std,
                    exts: &exts,
                    ext_dirs: &ext_dirs,
                    script_args,
                    report,
                    time,
                    heap_dump,
                },
            )
        }
        "build" => {
            let source = match std::fs::read_to_string(path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: cannot read `{path}`: {e}");
                    return ExitCode::from(2);
                }
            };
            let dest = out_path.unwrap_or_else(|| {
                std::path::Path::new(path)
                    .with_extension("tslc")
                    .to_string_lossy()
                    .into_owned()
            });
            build(path, &source, &dest, jit, enable_std, &exts, &ext_dirs)
        }
        "bindgen" => {
            let source = match std::fs::read_to_string(path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: cannot read `{path}`: {e}");
                    return ExitCode::from(2);
                }
            };
            let struct_name = bindgen_name.unwrap_or_else(|| default_struct_name(path));
            bindgen_cmd(
                path,
                &source,
                &struct_name,
                out_path.as_deref(),
                enable_std,
                &exts,
                &ext_dirs,
            )
        }
        "check" => {
            let source = match std::fs::read_to_string(path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: cannot read `{path}`: {e}");
                    return ExitCode::from(2);
                }
            };
            check(path, &source, enable_std, &exts, &ext_dirs, &decls, perf)
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

static STW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static GC_VERIFY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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
    exts: &[String],
    ext_dirs: &[String],
    argv: Vec<String>,
) -> ts_lite::Result<Vm> {
    let gc = ts_lite::GcConfig {
        incremental: !STW.load(std::sync::atomic::Ordering::Relaxed),
        verify: GC_VERIFY.load(std::sync::atomic::Ordering::Relaxed),
        ..Default::default()
    };
    let mut vm = Vm::with_config(ts_lite::VmConfig {
        jit,
        gc,
        ..ts_lite::VmConfig::default()
    });
    vm.set_args(argv);
    vm.register_fn("print", &[Type::Str], Type::Void, |cx, args| {
        println!("{}", cx.str(args[0]));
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

struct RunOpts<'a> {
    jit: bool,
    enable_std: bool,
    exts: &'a [String],
    ext_dirs: &'a [String],
    script_args: Vec<String>,
    report: bool,
    time: bool,
    heap_dump: bool,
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
    enable_std: bool,
    exts: &[String],
    ext_dirs: &[String],
) -> ExitCode {
    let mut vm = match new_vm(false, enable_std, exts, ext_dirs, Vec::new()) {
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

fn build(
    path: &str,
    source: &str,
    dest: &str,
    include_mir: bool,
    enable_std: bool,
    exts: &[String],
    ext_dirs: &[String],
) -> ExitCode {
    let mut vm = match new_vm(
        include_mir,
        enable_std,
        exts,
        ext_dirs,
        vec!["tsl".to_string(), path.to_string()],
    ) {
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

fn run(path: &str, input: &[u8], opts: RunOpts<'_>) -> ExitCode {
    let RunOpts {
        jit,
        enable_std,
        exts,
        ext_dirs,
        script_args,
        report,
        time,
        heap_dump,
    } = opts;
    let exec = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "tsl".to_string());
    let mut argv = vec![exec, path.to_string()];
    argv.extend(script_args);
    let mut vm = match new_vm(jit, enable_std, exts, ext_dirs, argv) {
        Ok(vm) => vm,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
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
    if time {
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
    if report {
        let (native, interpreted) = vm.function_tiers();
        eprintln!("native ({}): {}", native.len(), native.join(", "));
        eprintln!(
            "interpreted ({}): {}",
            interpreted.len(),
            interpreted.join(", ")
        );
    }
    if heap_dump {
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
        Ok(()) => ExitCode::SUCCESS,
        Err(Error::Compile { rendered, .. }) => {
            eprint!("{rendered}");
            ExitCode::FAILURE
        }
        Err(Error::Runtime(ref e)) if e.name == "ProcessExitError" => {
            let code = e
                .message
                .strip_prefix("process.exit(")
                .and_then(|s| s.strip_suffix(')'))
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(1);
            ExitCode::from(code as u8)
        }
        Err(e) => {
            eprintln!("uncaught {e}");
            ExitCode::FAILURE
        }
    }
}

/// Checks a script against the host functions of `tsl run` and those in
/// the declaration files.
/// Performance warning options of `tsl check` (design doc 1.2.4).
#[derive(Default, Clone, Copy)]
struct Perf {
    /// Treat P2 warnings as errors.
    deny: bool,
    /// Print a summary per function.
    report: bool,
    /// Also show P1 notes.
    verbose: bool,
}

fn check(
    path: &str,
    source: &str,
    enable_std: bool,
    exts: &[String],
    ext_dirs: &[String],
    decls: &[String],
    perf: Perf,
) -> ExitCode {
    let mut vm = match new_vm(
        false,
        enable_std,
        exts,
        ext_dirs,
        vec!["tsl".to_string(), path.to_string()],
    ) {
        Ok(vm) => vm,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut hosts = vm.host_sigs().to_vec();
    let sources = vm.sources_mut();
    for d in decls {
        let text = match std::fs::read_to_string(d) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("error: cannot read `{d}`: {e}");
                return ExitCode::from(2);
            }
        };
        let decl_file = sources.add(d, text);
        let (sigs, diags) = tsl_driver::host_declarations(sources, decl_file);
        if !diags.is_empty() {
            eprint!("{}", sources.render_all(&diags));
        }
        if diags.has_errors() {
            return ExitCode::FAILURE;
        }
        hosts.extend(sigs);
    }
    let file = sources.add(path, source);
    let mut diags = tsl_driver::check(sources, file, &hosts);
    if perf.report {
        eprint!("{}", tsl_driver::perf_report(sources, file, &diags));
    }
    if !perf.verbose {
        diags.retain(|d| !(d.is_perf() && d.severity == ts_lite::Severity::Info));
    }
    if perf.deny {
        tsl_driver::deny_dynamic(&mut diags);
    }
    if !diags.is_empty() {
        eprint!("{}", sources.render_all(&diags));
    }
    if diags.has_errors() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
