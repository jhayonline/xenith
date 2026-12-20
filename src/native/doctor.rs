//! `xenith doctor`: check that this machine can build Xenith programs, and say
//! how to fix what is missing.

use std::{path::Path, process::Command};

pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

pub fn run() -> Vec<Check> {
    let mut checks = vec![Check {
        name: "xenith",
        ok: true,
        detail: format!("{} (edition {})", super::project::VERSION, super::project::EDITION),
    }];
    let compiler = match Command::new("cc").arg("--version").output() {
        Ok(output) if output.status.success() => Check {
            name: "cc",
            ok: true,
            detail: String::from_utf8_lossy(&output.stdout)
                .lines()
                .next()
                .unwrap_or("found")
                .to_string(),
        },
        Ok(output) => Check {
            name: "cc",
            ok: false,
            detail: format!("`cc --version` failed: {}", String::from_utf8_lossy(&output.stderr).trim()),
        },
        Err(_) => Check {
            name: "cc",
            ok: false,
            detail: super::codegen::missing_c_compiler(),
        },
    };
    let have_compiler = compiler.ok;
    checks.push(compiler);
    if have_compiler {
        checks.push(build_sample());
    }
    checks
}

/// Compile, link and run a small program: the whole pipeline, including the
/// runtime's SQLite and OpenSSL libraries.
fn build_sample() -> Check {
    let directory = std::env::temp_dir().join(format!("xenith-doctor-{}", std::process::id()));
    let result = build_sample_in(&directory);
    let _ = std::fs::remove_dir_all(&directory);
    match result {
        Ok(()) => Check {
            name: "build",
            ok: true,
            detail: "compiled, linked and ran a test program".into(),
        },
        Err(detail) => Check {
            name: "build",
            ok: false,
            detail,
        },
    }
}

fn build_sample_in(directory: &Path) -> Result<(), String> {
    std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    let source = "function main() -> i32 { return 7; }";
    let program = super::syntax::parse(Path::new("doctor.xen"), source)
        .map_err(|_| "the test program did not parse".to_string())?;
    let typed = super::check::check(&program).map_err(|_| "the test program did not type-check".to_string())?;
    let object = directory.join("doctor.o");
    let executable = directory.join("doctor");
    super::codegen::emit_object(&typed, &object).map_err(|error| error.to_string())?;
    super::codegen::link_host(&object, &executable).map_err(|error| {
        let mut detail = error.to_string();
        if cfg!(target_os = "macos") {
            detail.push_str("\nhelp: install OpenSSL with `brew install openssl`, or set OPENSSL_DIR to an OpenSSL installation");
        } else {
            detail.push_str("\nhelp: install the SQLite and OpenSSL development packages, for example `sudo apt install libsqlite3-dev libssl-dev libcrypt-dev`");
        }
        detail
    })?;
    let status = Command::new(&executable).status().map_err(|error| error.to_string())?;
    if status.code() == Some(7) {
        Ok(())
    } else {
        Err(format!("the test program built but exited with {status}"))
    }
}
