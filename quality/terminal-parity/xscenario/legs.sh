#!/usr/bin/env bash
# Leg registry for xscenario/live.sh (issue #1767 re-audit). Sourced,
# not executed — defines the runnable legs, their cargo test arguments,
# per-leg deadlines and the independent expectation recorded in
# results.json. Adding a leg means adding it here AND wiring its env
# in live.sh's run_leg case.
#
# Legs (existing test inventory, no new evaluation-only release):
#   panel         right_panel_product — strict #1084 surface probe:
#                 17 right-panel surfaces classified; unimplemented
#                 surfaces must surface as explanation/loading gaps,
#                 never as operated. Needs HERDR_SOCKET + a PATH with
#                 no herdr executable (the rig asserts both).
#   last-row      live_terminal_last_row — isolated herdr + real Neovim:
#                 PTY rows/cols vs client grid at 3 viewports, last-row
#                 command-line input echo, re-attach, observe/split
#                 legs, pixel oracle for WinBar/MsgArea bands.
#   pointer       terminal_pointer suite — rendered-pixel drag-selection
#                 rig (#1763): wide-glyph edges, mixed rows, reverse
#                 drags, scrollback, scale, in-flight output.
#   remote-create workspace_create_tab_and_pane_input_stay_on_the_remote_machine
#                 (#1765/#1766 continuous scenario): delayed remote
#                 workspace.create ack/snapshot, seeded misrouting
#                 faults, tab.create, pane input on the remote link.
#   tab-create    tab_create* lib tests (#1766 re-audit): pending
#                 confirm is acked-tab-id only, fail-closed on missing
#                 id, distinct deadline expiry, no post-deadline ack
#                 resurrection, concurrent-client tab ignored.

LEG_NAMES="panel last-row pointer remote-create tab-create"

leg_timeout() {
  case "$1" in
    last-row) echo 2400 ;;
    *) echo 1200 ;;
  esac
}

# leg_args <leg> → cargo test arguments
leg_args() {
  case "$1" in
    panel)         echo "test -p ui-cpui --test shell_ops panel_coverage::right_panel_product -- --ignored --nocapture" ;;
    last-row)      echo "test -p ui-cpui --test terminal_live live_terminal_last_row -- --ignored --nocapture" ;;
    pointer)       echo "test -p ui-cpui --test terminal_pointer" ;;
    remote-create) echo "test -p ui-cpui --lib workspace_create_tab_and_pane_input_stay_on_the_remote_machine" ;;
    tab-create)    echo "test -p ui-cpui --lib tab_create" ;;
  esac
}

# leg_expectation <leg> → the independent expectation recorded in results
leg_expectation() {
  case "$1" in
    panel)
      echo "17 right-panel surfaces stay classified (openable_kinds == CASES); every surface resolves to explanation/snapshot/loading/absent-plugin/empty/data or a verified readback — unimplemented surfaces must NOT report Operated; unclassified or duplicate registration fails" ;;
    last-row)
      echo "Neovim HXGRID rows/cols == client grid at 3 viewports; :HXROW<n> typed on the last row echoes in the TUI; WinBar(top)+MsgArea(bottom) marker bands complete with glyph ink and styled cursor; re-attach and observe/split legs hold the observe contract (no PTY resize while demoted)" ;;
    pointer)
      echo "rendered-pixel drag selection matches cell truth for ASCII/wide glyphs at all edges, mixed rows, reverse drags, scrollback, scale 2 and in-flight output; copy text equals the painted selection" ;;
    remote-create)
      echo "remote workspace.create confirmed only by its own ack+snapshot (delayed result, wrong-machine rpc_result, foreign workspace_id and duplicate result seeded); tab.create then pane terminal_input lands on the remote machine's pane via the recording link — never the local one" ;;
    tab-create)
      echo "pending tab.create confirms only by the acked tab_id; ack without tab_id fails closed; snapshot/ack after the deadline expires distinctly; a concurrent client's tab on the same workspace never settles the request; pending pill dedups per (machine, workspace)" ;;
  esac
}
