//! `ui-cpui-host` — headless semantic conformance host for the CPUI
//! adapter (issue #915). Speaks the same JSON-lines protocol as
//! `ui-test-host` (see `src/host.rs`); run via
//! `harness/ui/adapters/cpui.ts`.

fn main() {
    ui_cpui::host::run();
}
