//! The `tsl` command line tool.

use std::process::ExitCode;

use ts_lite::{Error, Type, Vm};

const USAGE: &str = "usage: tsl <run|check> [--no-jit] [--jit-report] [--time] <file.ts>";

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
    args.retain(|a| a != "--jit-report");
    let report = args.len() != before;
    let before = args.len();
    args.retain(|a| a != "--time");
    let time = args.len() != before;
    let (cmd, path) = match args.as_slice() {
        [cmd, path] => (cmd.as_str(), path.as_str()),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let source = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read `{path}`: {e}");
            return ExitCode::from(2);
        }
    };
    match cmd {
        "run" => run(path, &source, jit, report, time),
        "check" => check(path, &source),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn new_vm(jit: bool) -> Vm {
    let mut vm = Vm::with_config(ts_lite::VmConfig {
        jit,
        ..ts_lite::VmConfig::default()
    });
    vm.register_fn("print", &[Type::Str], Type::Void, |cx, args| {
        println!("{}", cx.str(args[0]));
        Ok(0)
    })
    .expect("register print");
    vm
}

fn run(path: &str, source: &str, jit: bool, report: bool, time: bool) -> ExitCode {
    let mut vm = new_vm(jit);
    let result = vm.load(path, source);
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
        Err(e) => {
            eprintln!("uncaught {e}");
            ExitCode::FAILURE
        }
    }
}

fn check(path: &str, source: &str) -> ExitCode {
    let mut sources = ts_lite::SourceMap::new();
    let file = sources.add(path, source);
    let hosts = [tsl_hir::HostSig {
        module: None,
        name: "print".into(),
        params: vec![Type::Str],
        ret: Type::Void,
    }];
    let diags = tsl_driver::check(&mut sources, file, &hosts);
    if !diags.is_empty() {
        eprint!("{}", sources.render_all(&diags));
    }
    if diags.has_errors() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
