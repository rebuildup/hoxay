/**
 * The web-safe subset of a link target — parity with herdr's
 * `app::actions::safe_web_url` (src/app/actions.rs): only http(s) URLs
 * may be opened. `pane.link.activate` returns the raw OSC 8 URI or a
 * detected token without a scheme check, so every client must filter
 * before handing the URL to the OS (issue #1374).
 */
export function safeWebUrl(url: string): string | null {
  return url.startsWith("http://") || url.startsWith("https://") ? url : null;
}
