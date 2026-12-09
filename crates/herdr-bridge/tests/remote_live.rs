//! Live remote-machine leg (issue #1081 RC): drives the real
//! `SessionHub` + SSH connect path — the same wiring
//! `herdr-ui/src/core/bridge_host.rs` uses in the GPUI native host —
//! against a real saved SSH machine from herdr's `endpoints.json`.
//!
//! This covers everything the native UI does for a remote machine
//! except GPUI rendering itself: registry load, ssh-metadata, endpoint
//! resolution, ssh transport, remote `session.snapshot`, and the
//! `ready`/`snapshot`/`machine_status` frames the view consumes.
//!
//! ## Gating — never runs in CI, never touches the maintainer's live
//! session or registry state
//!
//! Requires `HERDR_BRIDGE_LIVE_MACHINE=<id>` (the endpoints.json `id`,
//! e.g. `device-windows`) and `HERDR_BRIDGE_LIVE_SESSION=<name>` naming
//! an already-running isolated herdr session (`herdr --session <name>
//! server`). The test copies the real `client/` state dir (endpoints
//! registry + ssh-metadata) into a temp `XDG_STATE_HOME` before the hub
//! reads it, and points `HERDR_SOCKET` at the isolated session. Without
//! the env vars the test returns immediately.
//!
//! ```sh
//! herdr --session ht3rmt server &
//! HERDR_BRIDGE_LIVE_SESSION=ht3rmt HERDR_BRIDGE_LIVE_MACHINE=device-windows \
//!   cargo test -p herdr-bridge --test remote_live -- --nocapture
//! ```

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use herdr_bridge::client_session::{ClientSession, ConnectFactory, SessionHub, SessionHubOptions};
use herdr_bridge::io::Connector;
use herdr_bridge::machines::{self, MachineListSource, MachineMetadataLoader};
use herdr_bridge::ssh::{self, EndpointResolver, SshTransport};
use herdr_bridge::{herdr_socket_path, lifecycle, socket_address};
use serde_json::{json, Value};

/* ------------------------------ env gate ------------------------------ */

struct LiveEnv {
    machine: String,
    /// Temp dirs keeping the bridge machine registry + herdr socket
    /// overrides away from the live profile (endpoints.json is copied
    /// in deliberately — the remote leg needs the real registry).
    _tmp: PathBuf,
}

fn live_env() -> Option<LiveEnv> {
    let machine = std::env::var("HERDR_BRIDGE_LIVE_MACHINE").ok()?;
    let session = std::env::var("HERDR_BRIDGE_LIVE_SESSION").ok()?;
    if machine.trim().is_empty() || session.trim().is_empty() {
        return None;
    }
    let home = std::env::var_os("HOME")?;
    let socket = PathBuf::from(home)
        .join(".config")
        .join("herdr")
        .join("sessions")
        .join(&session)
        .join("herdr.sock");
    if !socket.exists() {
        eprintln!(
            "remote_live: session {session} has no socket at {} — skipped",
            socket.display()
        );
        return None;
    }

    // Copy the real machine registry (`client/` = endpoints.json +
    // ssh-metadata) into an isolated XDG_STATE_HOME before any bridge
    // code reads it.
    let real_client = machines::state_dir(&machines::system_env);
    let real_client = PathBuf::from(real_client).join("client");
    if !real_client.join("endpoints.json").exists() {
        eprintln!(
            "remote_live: no endpoints.json at {} — skipped",
            real_client.display()
        );
        return None;
    }
    let tmp = std::env::temp_dir().join(format!("herdr-bridge-remote-live-{}", std::process::id()));
    let tmp_state = tmp.join("state");
    let tmp_client = tmp_state.join("herdr").join("client");
    copy_dir(&real_client, &tmp_client).ok()?;

    std::env::set_var("XDG_STATE_HOME", &tmp_state);
    std::env::set_var("HERDR_SOCKET", &socket);
    Some(LiveEnv { machine, _tmp: tmp })
}

fn copy_dir(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// `client_socket_path` from bridge_host.rs — the private bincode
/// endpoint socket derived from the api socket path.
fn client_socket_path() -> String {
    if let Ok(p) = std::env::var("HERDR_CLIENT_SOCKET_PATH") {
        if !p.trim().is_empty() {
            return socket_address(&p);
        }
    }
    let api = herdr_socket_path();
    let (dir, base) = match api.rfind(['/', '\\']) {
        Some(i) => (&api[..=i], &api[i + 1..]),
        None => ("", api.as_str()),
    };
    let stem = base
        .strip_suffix(".sock")
        .or_else(|| base.strip_suffix(".SOCK"))
        .unwrap_or(base);
    socket_address(&format!("{dir}{stem}-client.sock"))
}

/* -------------------------------- test --------------------------------- */

#[test]
fn remote_machine_connect_delivers_snapshot() {
    let Some(env) = live_env() else {
        eprintln!(
            "remote_live: HERDR_BRIDGE_LIVE_MACHINE/HERDR_BRIDGE_LIVE_SESSION not set — skipped"
        );
        return;
    };
    let machine = env.machine.clone();

    let frames: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = {
        let frames = frames.clone();
        Arc::new(move |v: Value| frames.lock().unwrap().push(v)) as Arc<dyn Fn(Value) + Send + Sync>
    };

    // Same wiring as herdr-ui BridgeHost::start (bridge_host.rs).
    let list_machines: MachineListSource =
        Arc::new(|| machines::load_saved_machines(&machines::system_env));
    let load_metadata: MachineMetadataLoader =
        Arc::new(|id| machines::load_machine_metadata(id, &machines::system_env));
    let resolver = EndpointResolver::new(SshTransport::system());
    let ssh_connect = ssh::ssh_connect_factory(
        list_machines.clone(),
        load_metadata.clone(),
        resolver.clone(),
    );
    let ssh_probe = ssh::ssh_probe_fetcher(
        list_machines.clone(),
        load_metadata.clone(),
        resolver.clone(),
    );
    let ssh_plugins =
        ssh::ssh_plugin_host_resolver(list_machines.clone(), load_metadata.clone(), resolver);
    let connect: ConnectFactory = Arc::new(move |id, detail, send| {
        if id == "local" {
            lifecycle::ensure_local_server()?;
            let api: Arc<dyn Connector> = Arc::new(herdr_bridge::io::SocketConnector::new(
                socket_address(&herdr_socket_path()),
            ));
            let client: Arc<dyn Connector> =
                Arc::new(herdr_bridge::io::SocketConnector::new(client_socket_path()));
            return ClientSession::start(api, client, id.to_string(), detail, send);
        }
        ssh_connect(id, detail, send)
    });

    let hub = Arc::new(SessionHub::with_options(
        sink,
        SessionHubOptions {
            connect: Some(connect),
            list_machines: Some(list_machines),
            probe_snapshot: Some(ssh_probe),
            machine_metadata: Some(load_metadata),
            plugin_host: Some(ssh_plugins),
            ..Default::default()
        },
    ));
    hub.start();

    // Wait for the registry refresh to publish the machine list, then
    // connect — the same `machine_connect` client frame the view sends.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let known = frames.lock().unwrap().iter().any(|f| {
            f["type"] == "machines"
                && f["machines"]
                    .as_array()
                    .map(|ms| ms.iter().any(|m| m["id"] == machine))
                    .unwrap_or(false)
        });
        if known {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for machines frame"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    hub.handle_frame(
        &protocol_codec::decode_client_frame(&json!({
            "type": "machine_connect",
            "machine": machine,
        }))
        .expect("machine_connect decodes"),
    );

    // SSH connect + remote snapshot can take a while (probe + session
    // fetch over the transport).
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut saw_ready = false;
    let mut workspaces: Vec<String> = Vec::new();
    loop {
        {
            let guard = frames.lock().unwrap();
            for f in guard.iter() {
                if f["type"] == "ready" && f["machine"] == machine {
                    saw_ready = true;
                    if let Some(ws) = f["snapshot"]["workspaces"].as_array() {
                        workspaces = ws
                            .iter()
                            .filter_map(|w| w["label"].as_str().map(str::to_string))
                            .collect();
                    }
                }
            }
        }
        if saw_ready {
            break;
        }
        // Surface connect failures instead of a bare timeout.
        let statuses: Vec<Value> = frames
            .lock()
            .unwrap()
            .iter()
            .filter(|f| f["type"] == "machine_status" && f["machine"] == machine)
            .cloned()
            .collect();
        if let Some(last) = statuses.last() {
            if last["status"] == "unreachable" || last["status"] == "error" {
                panic!("remote machine {machine} failed to connect: {last}");
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for ready frame from {machine}"
        );
        std::thread::sleep(Duration::from_millis(200));
    }

    // Evidence summary on stdout (captured by --nocapture).
    let guard = frames.lock().unwrap();
    let counts = |ty: &str| guard.iter().filter(|f| f["type"] == ty).count();
    println!(
        "remote_live: machine={machine} ready=1 snapshot_frames={} machines_frames={} \
         machine_status_frames={} workspaces={:?}",
        counts("snapshot"),
        counts("machines"),
        counts("machine_status"),
        workspaces,
    );
    for f in guard.iter().filter(|f| f["type"] == "machine_status") {
        println!("remote_live: status frame: {f}");
    }
    drop(guard);

    hub.close();
    assert!(saw_ready, "remote machine {machine} never became ready");
}
