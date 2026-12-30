//! Compiled into a temporary directory by the two packagers using the host rustc.
//! Keep the flags local to Cargo's release build and never print matched paths.
use std::{env, fs, process::Command};

fn build_flags(home: &str, encoded: Option<String>, plain: &str) -> String {
    // Cargo gives the encoded form precedence, even when it is explicitly empty.
    // Keep paths with spaces as a single argument and append our maps last.
    let mut flags = encoded.unwrap_or_else(|| {
        plain
            .split_ascii_whitespace()
            .collect::<Vec<_>>()
            .join("\x1f")
    });
    let mut append = |arg: &str| {
        if !flags.is_empty() {
            flags.push('\x1f');
        }
        flags.push_str(arg);
    };
    append(&format!("--remap-path-prefix={home}=/build"));
    if cfg!(windows) {
        let forward = home.replace('\\', "/");
        append(&format!("--remap-path-prefix={forward}=/build"));
        append(&format!(r"--remap-path-prefix=\\?\{home}=/build"));
    }
    if cfg!(all(windows, target_env = "msvc")) {
        // MSVC writes its own PDB reference into the executable.
        append("-Clink-arg=/PDBALTPATH:%_PDB%");
    }
    flags
}

fn normalize(mut bytes: Vec<u8>) -> Vec<u8> {
    // The ASCII root of a UTF-16 path survives either byte order and alignment.
    bytes.retain(|&b| b != 0);
    bytes.make_ascii_lowercase();
    for byte in &mut bytes {
        if *byte == b'\\' {
            *byte = b'/';
        }
    }
    // Also match JSON-escaped backslashes and escaped forward slashes.
    bytes.dedup_by(|a, b| *a == b'/' && *b == b'/');
    bytes
}

fn contains_private_path(bytes: Vec<u8>, home: &str) -> bool {
    let bytes = normalize(bytes);
    let profile = normalize(format!("{home}/").into_bytes());
    [b"/users/".as_slice(), b"/var/folders/", &profile]
        .iter()
        .any(|prefix| bytes.windows(prefix.len()).any(|w| w == *prefix))
}

fn main() -> Result<(), &'static str> {
    let home = env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map_err(|_| "Missing packaging user profile")?;
    if home.len() <= 1 || home.contains('\x1f') {
        return Err("Invalid packaging user profile");
    }
    let mut args = env::args_os().skip(1);
    match args.next().as_deref().and_then(|arg| arg.to_str()) {
        Some("cargo") => {
            let flags = build_flags(
                &home,
                env::var("CARGO_ENCODED_RUSTFLAGS").ok(),
                &env::var("RUSTFLAGS").unwrap_or_default(),
            );
            let status = Command::new(args.next().ok_or("Missing Cargo executable")?)
                .args(args)
                .env("CARGO_ENCODED_RUSTFLAGS", flags)
                .status()
                .map_err(|_| "Could not run Cargo")?;
            std::process::exit(status.code().unwrap_or(1))
        }
        Some("check") if args.len() > 0 => {
            for path in args {
                let bytes = fs::read(path).map_err(|_| "Cannot read packaged executable")?;
                if bytes.is_empty() || contains_private_path(bytes, &home) {
                    return Err("Empty executable or private build path in package");
                }
            }
            Ok(())
        }
        _ => Err("Expected cargo <executable> <args...> or check <files...>"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_cargo_precedence_and_spaces() {
        let home = "/Users/Build Agent";
        let map = "--remap-path-prefix=/Users/Build Agent=/build";
        let flags = build_flags(home, Some("--cfg\x1fmy_flag".into()), "-Cignored");
        assert!(flags.starts_with(&format!("--cfg\x1fmy_flag\x1f{map}")));
        assert!(build_flags(home, Some(String::new()), "-Cignored").starts_with(map));
        assert!(build_flags(home, None, "-C opt-level=1").starts_with("-C\x1fopt-level=1\x1f"));
    }

    #[test]
    fn detects_private_paths_without_matching_remapped_sources() {
        for path in [
            "/Users/test/.cargo",
            r"\/Users\/test\/source",
            "/private/var/folders/ab/tmp",
            r"C:\USERS\example\project",
            r"C:\\Users\\example\\source",
            "d:/users/example/source",
            "/custom/profile/.cargo",
        ] {
            assert!(contains_private_path(path.into(), "/custom/profile"));
            let mut wide = vec![0xff];
            wide.extend(path.encode_utf16().flat_map(u16::to_le_bytes));
            assert!(contains_private_path(wide, "/custom/profile"));
        }
        assert!(!contains_private_path(
            b"/build/.cargo/a.rs".into(),
            "/custom/profile"
        ));
    }
}
