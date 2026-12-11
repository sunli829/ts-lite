//! The `tsl` command line tool.

use std::process::ExitCode;

use ts_lite::{Error, Type, Vm};

const USAGE: &str = "\
usage: tsl run [--no-jit] [--no-std] [--jit-report] [--time] [--gc-stw] <file.ts> [args...]
       tsl check [--no-std] [--decl <host.d.ts>]... [--deny-dynamic] [--perf-report] [--perf-verbose] <file.ts>
       tsl dts";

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
    let before = args.len();
    args.retain(|a| a != "--no-jit");
    let jit = args.len() == before;
    let before = args.len();
    args.retain(|a| a != "--no-std");
    let enable_std = args.len() == before;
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
    let stw = args.len() != before;
    STW.store(stw, std::sync::atomic::Ordering::Relaxed);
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
    let mut decls = Vec::new();
    while let Some(i) = args.iter().position(|a| a == "--decl") {
        if i + 1 >= args.len() {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
        decls.push(args.remove(i + 1));
        args.remove(i);
    }
    if args == ["dts"] {
        print!(
            "{}",
            new_vm(false, enable_std, Vec::new()).host_declarations()
        );
        return ExitCode::SUCCESS;
    }
    if args.len() < 2 {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let cmd = args[0].as_str();
    let path = args[1].as_str();
    let script_args: Vec<String> = args[2..].to_vec();
    if cmd == "check" && !script_args.is_empty() {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let source = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read `{path}`: {e}");
            return ExitCode::from(2);
        }
    };
    match cmd {
        "run" => run(path, &source, jit, enable_std, script_args, report, time),
        "check" => check(path, &source, enable_std, &decls, perf),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

static STW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn new_vm(jit: bool, enable_std: bool, argv: Vec<String>) -> Vm {
    let gc = ts_lite::GcConfig {
        incremental: !STW.load(std::sync::atomic::Ordering::Relaxed),
        ..Default::default()
    };
    let mut vm = Vm::with_config(ts_lite::VmConfig {
        jit,
        gc,
        ..ts_lite::VmConfig::default()
    });
    vm.register_fn("print", &[Type::Str], Type::Void, |cx, args| {
        println!("{}", cx.str(args[0]));
        Ok(0)
    })
    .expect("register print");
    if enable_std {
        tsl_std::register_all_with_args(&mut vm, argv).expect("register stdlib");
    }
    vm
}

fn run(
    path: &str,
    source: &str,
    jit: bool,
    enable_std: bool,
    script_args: Vec<String>,
    report: bool,
    time: bool,
) -> ExitCode {
    let exec = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "tsl".to_string());
    let mut argv = vec![exec, path.to_string()];
    argv.extend(script_args);
    let mut vm = new_vm(jit, enable_std, argv);
    // The module, then the event loop (timers, host futures).
    let result = vm.load(path, source).and_then(|()| vm.block_on_idle());
    if time {
        let t = vm.load_timings();
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
        eprintln!(
            "compile {:.2} ms, jit {:.2} ms ({} functions), run {:.2} ms",
            ms(t.compile),
            ms(t.jit),
            vm.native_functions(),
            ms(t.init)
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

fn check(path: &str, source: &str, enable_std: bool, decls: &[String], perf: Perf) -> ExitCode {
    let mut vm = new_vm(false, enable_std, vec!["tsl".to_string(), path.to_string()]);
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
