use std::{fs, path::PathBuf, process::Command, time::SystemTime};

struct Profile(PathBuf);

impl Drop for Profile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn identity_flags_exit_without_starting_or_writing_a_profile() {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("hoxay-diagnose-{}-{nonce}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let profile = Profile(path);
    let keybinds = profile.0.join("keybinds.json");
    // A malformed override makes unintended startup initialization observable.
    fs::write(&keybinds, "{").unwrap();

    for flag in ["--diagnose", "--version", "-V"] {
        let output = Command::new(env!("CARGO_BIN_EXE_hoxay-cpui"))
            .arg(flag)
            .env("HERDR_T3_CONFIG_DIR", &profile.0)
            .env("HERDR_T3_STARTUP_DIAG", "1")
            .env("HERDR_SOCKET", profile.0.join("unused.sock"))
            .env("HERDR_SOCKET_PATH", profile.0.join("unused.sock"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{flag}: {:?}", output.status);
        assert!(
            output.stderr.is_empty(),
            "{flag}: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let identity: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(identity["host"], "cpui");
        assert!(identity["version"].is_string());
        assert!(identity["commit"].is_string());
        assert_eq!(identity["providers"]["ui"], "cpui");
        assert_eq!(identity["providers"]["terminal"], "ghostty-vt");
        assert_eq!(identity["providers"]["bridge"], "herdr-bridge");
        assert_eq!(fs::read_to_string(&keybinds).unwrap(), "{");
        let entries: Vec<_> = fs::read_dir(&profile.0)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(
            entries.as_slice(),
            std::slice::from_ref(&keybinds),
            "{flag} wrote to the profile"
        );
    }
}
