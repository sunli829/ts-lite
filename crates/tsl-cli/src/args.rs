//! The command line, and the settings it and the project file give.

use std::io::Write;

use ts_lite::{Type, Vm};

use crate::{config, tsconfig, Failure};

pub(crate) const USAGE: &str = "\
usage: tsl run [--config <tslite.json>] [--no-jit] [--no-std] [--ext <module>]... [--ext-dir <dir>]... [--tsconfig <tsconfig.json>] [--jit-report] [--time] [--gc-stw] [--gc-verify] [--heap-dump] [file.ts|file.tslc] [args...]
       tsl build [--config <tslite.json>] [--no-jit] [--no-std] [--ext <module>]... [--ext-dir <dir>]... [--tsconfig <tsconfig.json>] [-o <out.tslc>] [file.ts]
       tsl build --target js [--jsx <module>] [--tsconfig <tsconfig.json>] [-o <dir>] [file.ts]
       tsl check [--config <tslite.json>] [--no-std] [--ext <module>]... [--ext-dir <dir>]... [--decl <host.d.ts>]... [--tsconfig <tsconfig.json>] [--perf-report] [--perf-verbose] [file.ts]
       tsl bindgen [--config <tslite.json>] [--no-std] [--ext <module>]... [--ext-dir <dir>]... [--tsconfig <tsconfig.json>] [--name <StructName>] [-o <out.rs>] [file.ts]
       tsl dts [--config <tslite.json>] [--no-std] [--ext <module>]... [--ext-dir <dir>]...
       tsl doc [--no-std] [--no-prelude] [--exclude <pattern>]... [--title <title>] [--theme <theme>] [--custom-css <file>] [-o <dir>] [file.ts|dir]...

Options go before the file (`--` ends them); the arguments after the file
are the script's (`process.argv`).";

/// The parsed command line: options up to the file, then the file and the
/// script's own arguments (never read as options).
#[derive(Default)]
pub(crate) struct Cli {
    pub cmd: String,
    pub config: Option<String>,
    pub no_jit: bool,
    pub no_std: bool,
    pub jit_report: bool,
    pub time: bool,
    pub gc_stw: bool,
    pub gc_verify: bool,
    pub heap_dump: bool,
    pub perf: Perf,
    pub decls: Vec<String>,
    pub tsconfig: Option<String>,
    pub exts: Vec<String>,
    pub ext_dirs: Vec<String>,
    pub name: Option<String>,
    pub out: Option<String>,
    pub target: Option<String>,
    pub jsx: Option<String>,
    pub file: Option<String>,
    pub script_args: Vec<String>,
}

impl Cli {
    /// Parses `args` (without the program name) in one pass: the first
    /// positional argument is the command, the second the file; everything
    /// after the file belongs to the script. `--` ends the options.
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Cli, String> {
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

/// Performance warning options of `tsl check` (design doc 1.2.4).
#[derive(Default, Clone, Copy)]
pub(crate) struct Perf {
    /// Print a summary per function.
    pub report: bool,
    /// Also show P1 notes.
    pub verbose: bool,
}

/// The settings of a command: the command line over the project file.
#[derive(Default)]
pub(crate) struct Settings {
    pub jit: bool,
    pub enable_std: bool,
    pub gc: ts_lite::GcConfig,
    pub decls: Vec<String>,
    pub exts: Vec<String>,
    pub ext_dirs: Vec<String>,
    /// Of the `tsconfig.json` (`--tsconfig`).
    pub project: ts_lite::Project,
    /// The program to use when the command line has none.
    pub entry: Option<String>,
}

impl Settings {
    pub fn load(cli: &Cli) -> Result<Settings, Failure> {
        let file = config::load_config(cli.config.as_deref()).map_err(Failure::Setup)?;
        let project = match &cli.tsconfig {
            Some(path) => tsconfig::load(path).map_err(Failure::Setup)?,
            None => ts_lite::Project::default(),
        };
        let (cfg, base) = match file {
            Some((path, cfg)) => (cfg, path),
            None => Default::default(),
        };
        let flag = |cli: bool, cfg: Option<bool>| cli || cfg.unwrap_or(false);
        let paths = |cfg: &[String], cli: &[String]| -> Vec<String> {
            let cfg = cfg.iter().map(|p| config::resolve_rel(&base, p));
            cfg.chain(cli.iter().cloned()).collect()
        };
        Ok(Settings {
            jit: !flag(cli.no_jit, cfg.no_jit),
            enable_std: !flag(cli.no_std, cfg.no_std),
            gc: ts_lite::GcConfig {
                // Stop-the-world collections instead of incremental
                // marking (for comparisons).
                incremental: !flag(cli.gc_stw, cfg.gc_stw),
                verify: flag(cli.gc_verify, cfg.gc_verify),
                ..Default::default()
            },
            decls: paths(&cfg.decls, &cli.decls),
            exts: paths(&cfg.exts, &cli.exts),
            ext_dirs: paths(&cfg.ext_dirs, &cli.ext_dirs),
            project,
            entry: cfg.entry.map(|e| config::resolve_rel(&base, &e)),
        })
    }

    /// A VM with these settings, the function `print`, the standard library
    /// and the extensions.
    pub fn vm(&self, jit: bool, argv: Vec<String>) -> ts_lite::Result<Vm> {
        let mut vm = Vm::with_config(ts_lite::VmConfig {
            jit,
            gc: self.gc,
            ..ts_lite::VmConfig::default()
        });
        vm.set_args(argv);
        vm.set_project(self.project.clone());
        vm.register_fn("print", &[Type::Str], Type::Void, |cx, args| {
            // A closed pipe is ignored (`println!` would panic).
            let _ = writeln!(std::io::stdout().lock(), "{}", cx.str(args[0]));
            Ok(0)
        })?;
        if self.enable_std {
            register_std_extensions(&mut vm)?;
        }
        for ext in &self.exts {
            vm.load_native(ext)?;
        }
        for dir in &self.ext_dirs {
            vm.load_native_dir(dir)?;
        }
        Ok(vm)
    }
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
