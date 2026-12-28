//! Client. Wakes the daemon through `launchctl kickstart`, never by spawning it.

use std::error::Error;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use mic_macos_spike::{LABEL, socket_path};

const USAGE: &str = "usage: micspike status | request | capture [seconds] | quit";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let command = match words[..] {
        ["status" | "request" | "quit"] => words[0].to_owned(),
        ["capture"] => "capture 3".to_owned(),
        ["capture", secs] => format!("capture {secs}"),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(&command) {
        Ok(reply) => {
            print!("{reply}");
            match reply.lines().next() {
                Some("result=ok") => ExitCode::SUCCESS,
                Some("result=not_authorized") => ExitCode::from(5),
                _ => ExitCode::from(70),
            }
        }
        Err(e) => {
            eprintln!("daemon unreachable: {e}");
            ExitCode::from(3)
        }
    }
}

fn run(command: &str) -> Result<String, Box<dyn Error>> {
    let mut stream = match UnixStream::connect(socket_path()) {
        Ok(stream) => stream,
        Err(_) if command == "quit" => return Ok("result=ok\nnote=not running\n".into()),
        Err(_) => wake()?,
    };
    writeln!(stream, "{command}")?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply)?;
    Ok(reply)
}

fn wake() -> Result<UnixStream, Box<dyn Error>> {
    let started = Instant::now();
    let target = format!("gui/{}/{LABEL}", unsafe { libc::getuid() });
    let output = Command::new("/bin/launchctl")
        .args(["kickstart", &target])
        .output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().into());
    }
    // kickstart itself blocks while launchd throttles a job it spawned recently,
    // so the socket deadline starts only now.
    let kicked = Instant::now();
    while kicked.elapsed() < Duration::from_secs(5) {
        if let Ok(stream) = UnixStream::connect(socket_path()) {
            eprintln!("woke daemon in {} ms", started.elapsed().as_millis());
            return Ok(stream);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Err("kickstart succeeded but the socket never answered".into())
}
