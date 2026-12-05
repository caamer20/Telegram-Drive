import { invoke } from '@tauri-apps/api/core';

/** Preferred loopback port. The backend falls back to another one when it is taken. */
const DEFAULT_LOCAL_MEDIA_PORT = 14201;
const DEFAULT_LOCAL_MEDIA_ORIGIN = `http://localhost:${DEFAULT_LOCAL_MEDIA_PORT}`;

interface StartupHealth {
  streaming_port?: unknown;
  sponsor_port?: unknown;
}

function originForPort(port: unknown): string {
  return typeof port === 'number' && Number.isInteger(port) && port > 0 && port <= 65_535
    ? `http://localhost:${port}`
    : DEFAULT_LOCAL_MEDIA_ORIGIN;
}

/** Selected sponsor listener, refreshed per display cycle; failures never revert to media. */
export function localSponsorOrigin(): Promise<string | null> {
  return invoke<StartupHealth | null>('cmd_get_startup_health')
    .then(health => {
      const port = health?.sponsor_port ?? health?.streaming_port;
      return typeof port === 'number' && Number.isInteger(port) && port > 0 && port <= 65_535
        ? originForPort(port) : null;
    })
    .catch(() => null);
}
