use super::{Mode, Options, Status};
use eyejoker_sensor::{
    pawnio::{Device, Module},
    sample::{Cpu, Sampler},
    shm::{EyeJokerSensorV1, FLAG_AMD_SMU, FLAG_INTEL_MSR, Publisher},
};
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_PARAMETER, FILETIME, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler},
        Threading::{
            GetCurrentProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, WaitForSingleObject,
        },
    },
};

static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn stop(_: i32) {
    STOP.store(true, Ordering::Relaxed);
}
unsafe extern "system" fn console(event: u32) -> i32 {
    if matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
        stop(0);
        return 1;
    }
    0
}

fn created(handle: HANDLE) -> io::Result<u64> {
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    if unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime))
}

struct Shutdown(Option<OwnedHandle>);
impl Shutdown {
    fn install(pid: Option<u32>) -> io::Result<Self> {
        unsafe {
            if SetConsoleCtrlHandler(Some(console), 1) == 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::signal(libc::SIGTERM, stop as *const () as libc::sighandler_t)
                == libc::SIG_ERR as libc::sighandler_t
            {
                return Err(io::Error::other("cannot register SIGTERM handler"));
            }
            let Some(pid) = pid else {
                return Ok(Self(None));
            };
            let handle = OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            );
            if handle.is_null() {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
                    stop(0);
                    return Ok(Self(None));
                }
                return Err(error);
            }
            let parent = OwnedHandle::from_raw_handle(handle);
            // PID recycled before OpenProcess. Later reuse cannot change our handle.
            if created(handle)? > created(GetCurrentProcess())? {
                stop(0);
            }
            Ok(Self(Some(parent)))
        }
    }

    fn stopped(&self, delay: Duration) -> Result<bool, String> {
        let start = Instant::now();
        loop {
            if STOP.load(Ordering::Relaxed) {
                return Ok(true);
            }
            let remaining = delay.saturating_sub(start.elapsed());
            let slice = remaining.min(Duration::from_millis(50));
            if let Some(parent) = &self.0 {
                let ms = slice.as_nanos().div_ceil(1_000_000) as u32;
                match unsafe { WaitForSingleObject(parent.as_raw_handle(), ms) } {
                    WAIT_OBJECT_0 => return Ok(true),
                    WAIT_TIMEOUT => {}
                    _ => return Err(io::Error::last_os_error().to_string()),
                }
            } else {
                std::thread::sleep(slice);
            }
            if start.elapsed() >= delay {
                return Ok(STOP.load(Ordering::Relaxed));
            }
        }
    }
}

fn number(v: Option<f32>) -> String {
    v.map_or("null".into(), |v| v.to_string())
}

pub(super) fn run(
    options: &Options,
    cpu: &Cpu,
    module: Option<Module>,
    status: &mut Status,
) -> Result<(), String> {
    let shutdown = if options.mode == Mode::Daemon {
        Shutdown::install(options.parent)
            .map_err(|e| format!("cannot monitor shutdown or parent: {e}"))?
    } else {
        Shutdown(None)
    };
    if shutdown.stopped(Duration::ZERO)? {
        return Ok(());
    }
    let device = Device::open().map_err(|e| {
        format!("cannot open PawnIO; install the signed driver and check device permissions: {e}")
    })?;
    status.installed = true;
    status.version = Some(
        device
            .version()
            .map_err(|e| format!("PawnIO version query failed: {e}"))?,
    );
    let module = module.ok_or("unsupported CPU (requires AMD family 17h-1Ah or Intel x64)")?;
    device.load(module, &options.dir).map_err(|e| {
        format!(
            "cannot load {}; install signed PawnIO.Modules 0.2.12: {e}",
            options.dir.join(module.file()).display()
        )
    })?;
    let flag = match module {
        Module::Amd => FLAG_AMD_SMU,
        Module::Intel => FLAG_INTEL_MSR,
    };
    let mut sampler = Sampler::new(device, module, cpu);
    let mut publisher = if options.mode == Mode::Check {
        None
    } else {
        Some(Publisher::create().map_err(|e| format!("cannot create EyeJokerSensorV1: {e}"))?)
    };
    let interval = Duration::from_millis(options.interval.into());
    let mut last = Instant::now();
    sampler.sample(); // Prime the energy counter.
    while !shutdown.stopped(interval.saturating_sub(last.elapsed()))? {
        last = Instant::now();
        let sample = sampler.sample();
        status.temp = sample.temp.is_some();
        status.power = sample.power.is_some();
        if let Some(publisher) = &mut publisher {
            let ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_millis() as u64;
            publisher.publish(&EyeJokerSensorV1::new(
                ms,
                std::process::id(),
                flag,
                sample.temp,
                sample.power,
            ));
        }
        if options.mode == Mode::Once {
            println!(
                r#"{{"cpu_temp_c":{},"cpu_power_w":{},"source":"{}","vendor":"{}","family":{}}}"#,
                number(sample.temp),
                number(sample.power),
                sample.source,
                cpu.vendor,
                cpu.family
            );
        }
        if options.mode != Mode::Daemon {
            return if status.temp && status.power {
                Ok(())
            } else {
                Err("one or more package measurements unavailable".into())
            };
        }
    }
    Ok(())
}
