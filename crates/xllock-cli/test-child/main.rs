//! The child the process tests run under `xllock run`. Each argument is one
//! step, done in order:
//!
//! - `save=TEXT`: write TEXT to `XLLOCK_OUTPUT`
//! - `copy-base=TEXT`: write the base's bytes and then TEXT to `XLLOCK_OUTPUT`
//! - `modify-base`: append a byte to `XLLOCK_BASE`
//! - `take-output`: create the output's name in `XLLOCK_SERIES_DIR`
//! - `env=PATH`: write the three `XLLOCK_*` variables to PATH, one per line
//! - `append=PATH|TEXT`: append a line TEXT to PATH
//! - `touch=PATH`: create PATH
//! - `wait-for=PATH`: wait until PATH exists (at most 30 seconds)
//! - `hold=PATH`: open PATH with no sharing until the process ends
//! - `hold-output`: the same for `XLLOCK_OUTPUT`
//! - `mkdir-output`: create a folder at `XLLOCK_OUTPUT`
//! - `spawn=STEP;STEP…`: start another test child with those steps, not
//!   waiting for it
//! - `sleep=MS`, `print=TEXT` (stdout), `eprint=TEXT` (stderr), `exit=CODE`

use std::fs::OpenOptions;
use std::io::Write as _;
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn var(name: &str) -> PathBuf {
    std::env::var_os(name).unwrap_or_else(|| panic!("{name} is not set")).into()
}

fn main() {
    let mut held = Vec::new();
    for arg in std::env::args().skip(1) {
        let (step, value) = arg.split_once('=').unwrap_or((arg.as_str(), ""));
        match step {
            "save" => std::fs::write(var("XLLOCK_OUTPUT"), value).unwrap(),
            "copy-base" => {
                let mut bytes = std::fs::read(var("XLLOCK_BASE")).unwrap();
                bytes.extend_from_slice(value.as_bytes());
                std::fs::write(var("XLLOCK_OUTPUT"), bytes).unwrap();
            }
            "modify-base" => OpenOptions::new().append(true).open(var("XLLOCK_BASE")).unwrap().write_all(b"!").unwrap(),
            "take-output" => {
                let name = var("XLLOCK_OUTPUT").file_name().unwrap().to_owned();
                std::fs::write(var("XLLOCK_SERIES_DIR").join(name), "someone else").unwrap();
            }
            "env" => {
                let lines: Vec<String> = ["XLLOCK_BASE", "XLLOCK_OUTPUT", "XLLOCK_SERIES_DIR"]
                    .iter()
                    .map(|n| var(n).to_str().unwrap().to_owned())
                    .collect();
                std::fs::write(value, lines.join("\n")).unwrap();
            }
            "append" => {
                let (path, text) = value.split_once('|').unwrap();
                let mut file = OpenOptions::new().create(true).append(true).open(path).unwrap();
                writeln!(file, "{text}").unwrap();
            }
            "touch" => std::fs::write(value, "").unwrap(),
            "wait-for" => {
                let deadline = Instant::now() + Duration::from_secs(30);
                while !std::path::Path::new(value).exists() {
                    assert!(Instant::now() < deadline, "{value} never appeared");
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            "hold" => held.push(OpenOptions::new().read(true).write(true).share_mode(0).open(value).unwrap()),
            "mkdir-output" => std::fs::create_dir(var("XLLOCK_OUTPUT")).unwrap(),
            "hold-output" => {
                held.push(OpenOptions::new().read(true).write(true).share_mode(0).open(var("XLLOCK_OUTPUT")).unwrap());
            }
            "spawn" => {
                let exe = std::env::current_exe().unwrap();
                // Left running on purpose: the test is that xllock kills it.
                #[allow(clippy::zombie_processes)]
                std::process::Command::new(exe).args(value.split(';')).spawn().unwrap();
            }
            "sleep" => std::thread::sleep(Duration::from_millis(value.parse().unwrap())),
            "print" => println!("{value}"),
            "eprint" => eprintln!("{value}"),
            "exit" => std::process::exit(value.parse().unwrap()),
            other => panic!("unknown step {other}"),
        }
    }
}
