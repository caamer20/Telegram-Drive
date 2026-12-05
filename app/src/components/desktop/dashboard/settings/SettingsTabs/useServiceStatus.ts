import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useSettingsSession } from './SettingsSession';

// Never let a late poll overwrite a write, an edited port or a newer pane.
export function useServiceStatus<T extends { enabled: boolean; port: number }>(
    service: 'rest' | 'webdav', initial: T,
) {
    const session = useSettingsSession();
    const draft = session[service];
    const [status, setStatus] = useState(initial);
    const [loaded, setLoaded] = useState(false);
    const busy = draft.saving || draft.generating;
    const poll = service === 'webdav' || status.enabled;

    useEffect(() => {
        if (!session.active || busy) return;
        let cancelled = false;
        let timer: number | undefined;
        async function refresh() {
            try {
                const next = await invoke<T>(service === 'webdav' ? 'cmd_get_webdav_settings' : 'cmd_get_api_settings');
                if (!cancelled) setStatus(next);
            } catch {
                if (!cancelled && service === 'webdav') setStatus(previous => ({ ...previous, supported: false }));
            } finally {
                if (!cancelled) {
                    setLoaded(true);
                    if (poll) timer = window.setTimeout(refresh, 3000);
                }
            }
        }
        if (!loaded) void refresh();
        else if (poll) timer = window.setTimeout(refresh, 3000);
        return () => { cancelled = true; window.clearTimeout(timer); };
    }, [service, session.active, busy, loaded, poll]);

    return {
        ...draft, status, setStatus, loading: !loaded || busy,
        port: draft.port ?? String(status.port),
        credential: session.open ? draft.credential : null,
        capture: session.capture,
    };
}
