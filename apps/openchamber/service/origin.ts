// The loopback origin of OpenChamber's own message index, from the environment or its settings file.

/** The origin for a valid port in `OPENCHAMBER_DESKTOP_PORT`, else in the settings file text. Null when neither gives a valid port. */
export function desktopOrigin(envPort: string | undefined, settingsText: string | null): string | null {
  let port = (envPort ?? '').trim();
  if (!port) {
    try {
      const settings = JSON.parse(settingsText ?? '') as { desktopLocalPort?: unknown };
      port = String(settings.desktopLocalPort ?? '');
    } catch {
      port = '';
    }
  }
  return /^\d{2,5}$/.test(port) ? `http://127.0.0.1:${port}` : null;
}
