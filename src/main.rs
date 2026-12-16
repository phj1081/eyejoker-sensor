use eyejoker_sensor::{pawnio::Module, sample::Cpu};
use std::{env, ffi::OsString, path::PathBuf, process::ExitCode};

#[cfg(windows)]
mod windows;

const USAGE: &str = "eyejoker-sensor (--check | --once | --daemon [--interval-ms N] [--parent-pid PID]) [--modules-dir PATH]";

#[derive(PartialEq, Eq, Debug, Clone, Copy)]
enum Mode {
    Check,
    Once,
    Daemon,
}

#[derive(Debug)]
struct Options {
    mode: Mode,
    dir: PathBuf,
    interval: u32,
    parent: Option<u32>,
}

fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Options, String> {
    let mut args = args.into_iter();
    let mut mode = None;
    let mut dir = None;
    let mut interval = None;
    let mut parent = None;
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .filter(|v| !v.is_empty() && !v.to_string_lossy().starts_with("--"))
                .ok_or_else(|| USAGE.to_owned())
        };
        match arg.to_str() {
            Some("--check") if mode.is_none() => mode = Some(Mode::Check),
            Some("--once") if mode.is_none() => mode = Some(Mode::Once),
            Some("--daemon") if mode.is_none() => mode = Some(Mode::Daemon),
            Some("--modules-dir") if dir.is_none() => dir = Some(PathBuf::from(value()?)),
            Some("--interval-ms") if interval.is_none() => {
                interval = Some(
                    value()?
                        .to_string_lossy()
                        .parse::<u32>()
                        .ok()
                        .filter(|v| *v > 0)
                        .ok_or("expected a positive interval")?,
                );
            }
            Some("--parent-pid") if parent.is_none() => {
                parent = Some(
                    value()?
                        .to_string_lossy()
                        .parse::<u32>()
                        .ok()
                        .filter(|v| *v != 0 && *v != std::process::id())
                        .ok_or("invalid parent PID")?,
                );
            }
            _ => return Err(USAGE.into()),
        }
    }
    let mode = mode.ok_or(USAGE)?;
    if mode != Mode::Daemon && (interval.is_some() || parent.is_some()) {
        return Err(USAGE.into());
    }
    let dir = match dir {
        Some(dir) => dir,
        None => env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name("modules"),
    };
    Ok(Options {
        mode,
        dir,
        interval: interval.unwrap_or(250),
        parent,
    })
}

struct Status {
    installed: bool,
    version: Option<String>,
    found: bool,
    temp: bool,
    power: bool,
}

impl Status {
    fn print(&self, cpu: &Cpu) {
        // Vendor is selected from fixed literals. Version contains only decimal digits and dots.
        let version = self
            .version
            .as_ref()
            .map_or("null".into(), |v| format!(r#""{v}""#));
        println!(
            r#"{{"pawnio_installed":{},"pawnio_version":{},"cpu_vendor":"{}","cpu_family":{},"modules_found":{},"can_read_temp":{},"can_read_power":{}}}"#,
            self.installed, version, cpu.vendor, cpu.family, self.found, self.temp, self.power
        );
    }
}

fn run(options: Options) -> Result<(), String> {
    #[cfg(target_arch = "x86_64")]
    let cpu = Cpu::detect();
    #[cfg(not(target_arch = "x86_64"))]
    let cpu = Cpu {
        vendor: "unknown",
        family: 0,
        brand: String::new(),
    };

    let module = Module::select(cpu.vendor, cpu.family);
    let status = Status {
        installed: false,
        version: None,
        found: module.is_some_and(|m| options.dir.join(m.file()).is_file()),
        temp: false,
        power: false,
    };
    #[cfg(windows)]
    let (result, status) = {
        let mut status = status;
        let result = windows::run(&options, &cpu, module, &mut status);
        (result, status)
    };
    #[cfg(not(windows))]
    let result = {
        let _ = (options.interval, options.parent);
        Err("PawnIO requires Windows x64".into())
    };
    if options.mode == Mode::Check {
        status.print(&cpu);
    }
    result
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match parse(args).and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn options(s: &str) -> Result<Options, String> {
        parse(s.split_whitespace().map(OsString::from))
    }
    #[test]
    fn parse_modes_and_paths() {
        let opts = options("--daemon --parent-pid 42 --modules-dir custom").unwrap();
        assert_eq!(opts.dir, PathBuf::from("custom"));
        assert_eq!(opts.interval, 250);
        assert_eq!(opts.parent, Some(42));
        assert_eq!(options("--interval-ms 500 --daemon").unwrap().interval, 500);
        assert_eq!(options("--check").unwrap().mode, Mode::Check);
        assert_eq!(options("--once").unwrap().mode, Mode::Once);
    }
    #[test]
    fn reject_ambiguous_or_invalid_args() {
        for s in [
            "",
            "--daemon --once",
            "--check --check",
            "--once --parent-pid 42",
            "--check --interval-ms 1",
            "--daemon --interval-ms 0",
            "--daemon --parent-pid 0",
            "--daemon --parent-pid abc",
            "--once --modules-dir",
            "--daemon --modules-dir --once",
            "--daemon --unknown",
        ] {
            assert!(options(s).is_err(), "{s}");
        }
    }
}
