//! Minimal microphone daemon. Meant to run only as a LaunchAgent, from its
//! signed bundle. `micspiked identity` is the one mode that works outside
//! launchd: it reports who macOS holds responsible and never touches audio.

use std::error::Error;
use std::ffi::{CStr, c_int};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use mic_macos_spike::{LABEL, Level, MAX_CAPTURE_SECS, PROMPT_WAIT_SECS};
use objc2::runtime::Bool;
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use objc2_foundation::NSBundle;

type Reply = Result<String, Box<dyn Error>>;

fn main() -> Result<(), Box<dyn Error>> {
    if std::env::args().nth(1).as_deref() == Some("identity") {
        print!("{}", status());
        return Ok(());
    }
    // Started from a shell, macOS would attribute the microphone to the terminal.
    if std::env::var("XPC_SERVICE_NAME").as_deref() != Ok(LABEL) {
        return Err(format!("not started by launchd as {LABEL}; use launchctl kickstart").into());
    }

    let listener = bind()?;
    eprint!("started\n{}", status());
    for stream in listener.incoming() {
        if let Err(e) = serve(stream?) {
            eprintln!("client error: {e}");
        }
    }
    Ok(())
}

/// Binds the socket inside a private directory, replacing only an orphan.
fn bind() -> Result<UnixListener, Box<dyn Error>> {
    let dir = mic_macos_spike::runtime_dir();
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let meta = std::fs::symlink_metadata(&dir)?;
    let uid = unsafe { libc::getuid() };
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o777 != 0o700 {
        return Err(format!("{} must be a 0700 directory owned by {uid}", dir.display()).into());
    }
    let path = mic_macos_spike::socket_path();
    if std::fs::symlink_metadata(&path).is_ok() {
        if UnixStream::connect(&path).is_ok() {
            return Err("another instance is already listening".into());
        }
        std::fs::remove_file(&path)?;
    }
    unsafe { libc::umask(0o077) };
    Ok(UnixListener::bind(&path)?)
}

fn serve(mut stream: UnixStream) -> Result<(), Box<dyn Error>> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    let words: Vec<&str> = line.split_whitespace().collect();
    eprintln!("command: {words:?}");
    let reply = match words[..] {
        ["status"] => Ok(status()),
        ["request"] => request(),
        ["capture", secs] => capture(secs),
        ["quit"] => {
            stream.write_all(b"result=ok\n")?;
            let _ = std::fs::remove_file(mic_macos_spike::socket_path());
            std::process::exit(0);
        }
        _ => Err("unknown command".into()),
    };
    let text = reply.unwrap_or_else(|e| format!("result=error\nerror={e}\n"));
    eprint!("{text}");
    stream.write_all(text.as_bytes())?;
    Ok(())
}

fn authorization() -> AVAuthorizationStatus {
    // SAFETY: AVMediaTypeAudio is a media type this call accepts. Reading the
    // status never prompts.
    unsafe {
        AVCaptureDevice::authorizationStatusForMediaType(AVMediaTypeAudio.expect("AVFoundation"))
    }
}

fn authorization_name() -> &'static str {
    match authorization() {
        AVAuthorizationStatus::NotDetermined => "not_determined",
        AVAuthorizationStatus::Restricted => "restricted",
        AVAuthorizationStatus::Denied => "denied",
        AVAuthorizationStatus::Authorized => "authorized",
        _ => "unknown",
    }
}

fn status() -> String {
    let pid = std::process::id() as i32;
    let ppid = std::os::unix::process::parent_id();
    let bundle = NSBundle::mainBundle()
        .bundleIdentifier()
        .map_or("none".into(), |id| id.to_string());
    let responsible = responsible_pid(pid);
    format!(
        "result=ok\nbuild={}\nauthorization={}\nbundle_id={bundle}\npid={pid}\nppid={ppid}\n\
         responsible_pid={}\nresponsible_path={}\n",
        option_env!("MICSPIKE_BUILD_ID").unwrap_or("dev"),
        authorization_name(),
        responsible.map_or("unknown".into(), |p| p.to_string()),
        responsible
            .and_then(process_path)
            .unwrap_or("unknown".into()),
    )
}

/// The process TCC charges for our privacy requests. Private symbol, resolved at
/// run time: acceptable as spike evidence, not something to ship.
fn responsible_pid(pid: i32) -> Option<i32> {
    // SAFETY: the symbol, when present, has this signature (pid_t -> pid_t).
    unsafe {
        let symbol = libc::dlsym(
            libc::RTLD_DEFAULT,
            c"responsibility_get_pid_responsible_for_pid".as_ptr(),
        );
        if symbol.is_null() {
            return None;
        }
        let f: extern "C" fn(c_int) -> c_int = std::mem::transmute(symbol);
        Some(f(pid)).filter(|p| *p > 0)
    }
}

fn process_path(pid: i32) -> Option<String> {
    let mut buffer = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer is writable for the length passed.
    let len = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    (len > 0).then(|| {
        CStr::from_bytes_until_nul(&buffer)
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    })
}

/// The only code path allowed to make macOS show the prompt.
fn request() -> Reply {
    let before = authorization_name();
    if authorization() == AVAuthorizationStatus::NotDetermined {
        let (tx, rx) = mpsc::channel();
        let handler = block2::RcBlock::new(move |_granted: Bool| {
            let _ = tx.send(());
        });
        // SAFETY: valid media type; the framework copies the block it keeps.
        unsafe {
            AVCaptureDevice::requestAccessForMediaType_completionHandler(
                AVMediaTypeAudio.expect("AVFoundation"),
                &handler,
            );
        }
        rx.recv_timeout(Duration::from_secs(PROMPT_WAIT_SECS))
            .map_err(|_| "the prompt was not answered in time")?;
    }
    Ok(format!(
        "result=ok\nbefore={before}\nauthorization={}\n",
        authorization_name()
    ))
}

fn capture(secs: &str) -> Reply {
    // Opening the input while undecided would itself trigger the prompt.
    if authorization() != AVAuthorizationStatus::Authorized {
        return Ok(format!(
            "result=not_authorized\nauthorization={}\n",
            authorization_name()
        ));
    }
    let secs: u64 = secs.parse()?;
    if !(1..=MAX_CAPTURE_SECS).contains(&secs) {
        return Err(format!("seconds must be between 1 and {MAX_CAPTURE_SECS}").into());
    }

    let started = Instant::now();
    let device = cpal::default_host()
        .default_input_device()
        .ok_or("no input device")?;
    let config = device.default_input_config()?;
    if config.sample_format() != cpal::SampleFormat::F32 {
        return Err(format!("unsupported sample format {:?}", config.sample_format()).into());
    }

    // (level, time to first block, last stream error)
    let shared = Arc::new(Mutex::new((
        Level::default(),
        None::<Duration>,
        None::<String>,
    )));
    let (on_data, on_error) = (shared.clone(), shared.clone());
    let stream = device.build_input_stream(
        config.config(),
        move |data: &[f32], _: &_| {
            let mut s = on_data.lock().unwrap();
            s.1.get_or_insert_with(|| started.elapsed());
            s.0.add(data);
        },
        move |e| on_error.lock().unwrap().2 = Some(e.to_string()),
        None,
    )?;
    stream.play()?;
    std::thread::sleep(Duration::from_secs(secs));
    drop(stream);

    let (level, first_block, stream_error) = shared.lock().unwrap().clone();
    let result = match (level.samples, level.nonzero) {
        (0, _) => "no_samples",
        (_, 0) => "all_zero",
        _ => "ok",
    };
    Ok(format!(
        "result={result}\ndevice={}\nsample_rate={}\nchannels={}\nsamples={}\nnonzero={}\n\
         rms_dbfs={:.1}\npeak_dbfs={:.1}\nfirst_block_ms={}\nstream_error={}\n",
        device.description()?.name(),
        config.sample_rate(),
        config.channels(),
        level.samples,
        level.nonzero,
        level.rms_dbfs(),
        level.peak_dbfs(),
        first_block.map_or("none".into(), |d| d.as_millis().to_string()),
        stream_error.unwrap_or("none".into()),
    ))
}
